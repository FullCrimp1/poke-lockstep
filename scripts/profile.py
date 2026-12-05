#!/usr/bin/env python3
"""Where an engine's instructions go, through inlining.

The throughput examples (crates/engine*/examples/throughput.rs) sample their workloads every 4999
user-space instructions when PROF_SAMPLES names a file (examples/common/sampler.rs). This script
maps the samples to source with `addr2line -i`, which lists the inlined frames at each address:
sampling profilers (pprof) name only the function a sample landed in, which hides most of the
engine (inlined) and misnames merged bodies (LLVM's function merging). Samples in a library
(memcpy, malloc) are named from its symbols, and attributed to their caller through the return
address the sampler also records (right for leaves such as memcpy, not for malloc).

    CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_TARGET_DIR=target/prof \\
        cargo build --release --example throughput -p poke-lockstep-sleek
    PROF_SAMPLES=samples.txt target/prof/release/examples/throughput
    scripts/profile.py target/prof/release/examples/throughput samples.txt [MODE [ARG]] [-n N]

Line tables do not change the generated code. Modes (percentages of all samples):
    outer            the function the code physically sits in (the default)
    self             the innermost function, inlined or not
    line             the innermost source line in the workspace's crates
    statements FN    for code physically in FN, the statement of FN's own body it belongs to
    within FN        for code physically in FN, the innermost line
    inside FILE:LINE for samples under that line (e.g. engine/src/turn/moves.rs:580), the
                     workspace frame just inside it
    callers KEY      for samples under a line containing KEY, the workspace frame around it
    leaf             library samples (memcpy, malloc) by their caller
"""

import argparse
import bisect
import collections
import os
import re
import subprocess
import sys


def read_maps(path):
    maps = []
    for line in open(path):
        fields = line.rstrip("\n").split(maxsplit=5)
        if len(fields) >= 6 and "x" in fields[1]:
            start, end = (int(x, 16) for x in fields[0].split("-"))
            maps.append((start, end, int(fields[2], 16), fields[5]))
    return maps


def load_segments(exe):
    """The executable's LOAD segments as (file offset, virtual address, size): the mappings
    give file offsets, while addr2line and nm want virtual addresses, which differ by the
    segment's shift (0x1000 in some links) and would put every sample in the wrong function."""
    out = subprocess.run(["readelf", "-lW", exe], capture_output=True, text=True).stdout
    segments = []
    for line in out.splitlines():
        fields = line.split()
        if len(fields) >= 6 and fields[0] == "LOAD":
            segments.append((int(fields[1], 16), int(fields[2], 16), int(fields[4], 16)))
    return segments


def to_vaddr(segments, offset):
    # A mapping starts at the segment's page, so match from the page's start, last segment
    # first (the shared page at the end of one segment belongs to the next one's mapping).
    for file_offset, vaddr, size in reversed(segments):
        page = file_offset & ~0xFFF
        if page <= offset < file_offset + size:
            return offset - page + (vaddr & ~0xFFF)
    return offset


def library_symbols(lib, cache):
    if lib not in cache:
        out = subprocess.run(["nm", "--defined-only", lib], capture_output=True, text=True).stdout
        if not out:
            out = subprocess.run(
                ["nm", "-D", "--defined-only", lib], capture_output=True, text=True
            ).stdout
        symbols = []
        for line in out.splitlines():
            fields = line.split()
            if len(fields) == 3 and fields[1] in "tTwWiI":
                symbols.append((int(fields[0], 16), fields[2]))
        symbols.sort()
        cache[lib] = ([a for a, _ in symbols], [s for _, s in symbols])
    return cache[lib]


def symbol_at(lib, offset, cache):
    starts, names = library_symbols(lib, cache)
    i = bisect.bisect_right(starts, offset) - 1
    return names[i] if i >= 0 else "?"


def short_function(name):
    for _ in range(3):
        name = re.sub(r"<[^<>]*>", "", name)
    name = re.sub(r"::\{closure#\d+\}", "{closure}", name)
    parts = name.split("::")
    return "::".join(parts[-2:])


def short_location(location):
    location = re.sub(r" \(discriminator \d+\)", "", location)
    m = re.search(r"(crates/[^:]*|library/[^:]*|src/[^:]*):(\d+)", location)
    if m:
        return m.group(1).replace("crates/", "", 1) + ":" + m.group(2)
    return location.split("/")[-1]


def ours(location):
    return "/crates/" in location


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("exe")
    parser.add_argument("samples")
    parser.add_argument("mode", nargs="?", default="outer")
    parser.add_argument("arg", nargs="?")
    parser.add_argument("-n", type=int, default=40, help="rows to show")
    args = parser.parse_args()

    maps = read_maps(args.samples + ".maps")
    exe = os.path.realpath(args.exe)
    in_exe = lambda path: os.path.realpath(path) == exe
    segments = load_segments(args.exe)

    def exe_offset(address):
        for start, end, offset, path in maps:
            if start <= address < end:
                return to_vaddr(segments, address - start + offset) if in_exe(path) else None
        return None

    cache = {}
    counts = collections.Counter()
    library = collections.Counter()
    leaves = []
    total = 0
    for line in open(args.samples):
        if not line.strip():
            continue
        ip, stack_top = (int(x, 16) for x in line.split())
        total += 1
        for start, end, offset, path in maps:
            if start <= ip < end:
                if in_exe(path):
                    counts[to_vaddr(segments, ip - start + offset)] += 1
                else:
                    name = symbol_at(path, ip - start + offset, cache)
                    library[os.path.basename(path) + ":" + name] += 1
                    caller = exe_offset(stack_top)
                    if caller is not None:
                        # The return address follows the call: look up the call itself.
                        leaves.append((name, caller - 1))
                break
        else:
            library["[unmapped]"] += 1

    addresses = sorted(set(counts) | {c for _, c in leaves})
    out = subprocess.run(
        ["addr2line", "-a", "-f", "-i", "-C", "-e", args.exe],
        input="\n".join(f"0x{a:x}" for a in addresses),
        capture_output=True,
        text=True,
    ).stdout.split("\n")
    # Each address: its line, then (function, location) pairs, innermost first.
    frames = {}
    current = None
    i = 0
    while i < len(out):
        if out[i].startswith("0x"):
            current = int(out[i], 16)
            frames[current] = []
            i += 1
        elif current is not None and i + 1 < len(out):
            frames[current].append((out[i], out[i + 1]))
            i += 2
        else:
            i += 1

    def show(title, counter):
        print(f"== {title}")
        for name, n in counter.most_common(args.n):
            print(f"{100 * n / total:6.2f}%  {name[:160]}")

    print(f"{total} samples; outside the executable {100 * sum(library.values()) / total:.2f}%")
    for name, n in library.most_common(min(args.n, 10)):
        print(f"{100 * n / total:6.2f}%  {name}")

    found = collections.Counter()
    mode, key = args.mode, args.arg
    if mode in ("statements", "within", "inside", "callers") and not key:
        sys.exit(f"{mode} needs an argument")
    if mode == "leaf":
        for name, caller in leaves:
            chain = [short_location(loc) for _, loc in frames.get(caller, []) if ours(loc)]
            found[name + " < " + " < ".join(chain[:3])] += 1
        show("library samples by caller", found)
        return
    for address, n in counts.items():
        chain = frames.get(address, [])
        if not chain:
            found["??"] += n if mode in ("outer", "self", "line") else 0
            continue
        locations = [short_location(loc) for _, loc in chain]
        outer = chain[-1][0]
        if mode == "outer":
            found[short_function(outer)] += n
        elif mode == "self":
            found[short_function(chain[0][0])] += n
        elif mode == "line":
            mine = [loc for (_, raw), loc in zip(chain, locations) if ours(raw)]
            found[mine[0] if mine else "(none)"] += n
        elif mode == "statements" and short_function(outer).endswith(key):
            mine = [loc for (_, raw), loc in zip(chain, locations) if ours(raw)]
            found[mine[-1] if mine else "(none)"] += n
        elif mode == "within" and short_function(outer).endswith(key):
            found[locations[0]] += n
        elif mode == "inside" and key in locations:
            j = locations.index(key)
            inner = [loc for (_, raw), loc in zip(chain[:j], locations[:j]) if ours(raw)]
            found[inner[-1] if inner else "(the line itself)"] += n
        elif mode == "callers":
            for j, loc in enumerate(locations):
                if key in loc:
                    around = [l for (_, raw), l in zip(chain[j + 1 :], locations[j + 1 :])
                              if ours(raw) and key not in l]
                    found[around[0] if around else "(outermost)"] += n
                    break
    show(f"{mode} {key or ''}".strip(), found)


if __name__ == "__main__":
    main()
