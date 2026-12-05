#!/usr/bin/env python3
"""Mutation check: break the engine on purpose and report which tests notice.

Usage: scripts/mutate.py SPEC.json [SPEC.json ...] [NAME ...] [--battles] [--jobs N]

Each SPEC.json is a list of {"name", "old", "new"}, with optional "file" and "note". A mutation
replaces the one exact occurrence of "old" with "new": in "file" (relative to the repo root) if it
occurs there once, otherwise in the one .rs file of the spec's crate where it occurs once, so specs
survive code moving between files. A spec belongs to the crate whose mutations/ folder holds it
(crates/engine or crates/engine-all, the two engines sharing most of their code), and its
mutants run that crate's tests; a "file" named in a crate both engines build on (crates/battle-api)
is mutated too, under the spec's crate's tests. Only the named mutations run if names are
given. Each runs the scenario tests (and the random battles with --battles) and prints the
failing tests and how many runs differed. The committed specs are in crates/engine/mutations/
and crates/engine-all/mutations/.

A mutation no test fails is reported as NOT CAUGHT: add or sharpen a scenario, or, if it cannot
be observed, say why in its "note" (shown as "known"). The exit status is 1 if any mutation was
not caught without a note, did not compile, or could not be placed. A spec retired because the
behaviour it broke is gone (it carries "retired": why, and lives in mutations/retired.json) is
skipped silently.

The working tree is never edited: each of the N jobs (default 1) works in its own copy under
target/mutants/<n> (crates, data, tools and the Cargo files, synced at the start; vendor linked),
with its own build directory, so later runs rebuild incrementally. More jobs only help on a
machine the scenario tests do not saturate: on a 16-core machine they keep every core busy, and
4 jobs ran no faster than 1 (about 24 s a mutation; about 10 s on a faster machine, 2026-10-08).
Builds use the `fast` profile.

Each mutant's tests run in a systemd scope of their own under a memory limit (MUTATE_MEMORY, 5G by
default) where the user's systemd allows: see memory_cap. Run it from the main checkout: a fresh
worktree has no target/oracle-cache, so every scenario would replay on Showdown.
"""

import json
import os
import queue
import re
import signal
import subprocess
import sys
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MUTANTS = ROOT / "target" / "mutants"
COPIED = ["crates", "data", "tools", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]

running: set[subprocess.Popen] = set()
print_lock = threading.Lock()


def memory_cap() -> list[str]:
    """The command prefix that runs a mutant's tests in their own systemd scope under a memory
    limit (MUTATE_MEMORY, 5G by default; "off" for none), or nothing where the user's systemd
    cannot make one (a note says so). A mutant can loop allocating without end: on 2026-10-09
    one took over 6 GB and, uncapped, the user's whole session with it. A killed test binary
    counts as CRASHED, so caught."""
    limit = os.environ.get("MUTATE_MEMORY", "5G")
    if limit == "off":
        return []
    scope = ["systemd-run", "--user", "--scope", "--quiet"]
    try:
        works = subprocess.run([*scope, "true"], capture_output=True).returncode == 0
    except FileNotFoundError:
        works = False
    if not works:
        print("note: no systemd user scope here, so the mutants' tests run without a memory cap")
        return []
    return [*scope, "-p", f"MemoryMax={limit}", "-p", "MemorySwapMax=0", "--"]


CAP: list[str] = []


def spec_crate(spec: str) -> Path:
    """The crate a spec file belongs to: the one whose mutations/ folder holds it."""
    path = Path(spec).resolve()
    if path.parent.name != "mutations" or path.parent.parent.parent != ROOT / "crates":
        sys.exit(f"{spec}: specs live in crates/<crate>/mutations/")
    return path.parent.parent


def locate(mutation: dict, crate: Path, sources: dict[Path, str]) -> Path | None:
    """The file of `crate` where the mutation's "old" occurs exactly once (see the module docs)."""
    old = mutation["old"]
    named = ROOT / mutation["file"] if "file" in mutation else None
    # A named file in a crate both engines use (crates/battle-api's choice lists) counts too.
    shared = named is not None and not any(
        named.is_relative_to(ROOT / "crates" / engine) for engine in ("engine", "engine-all"))
    if (named in sources and (named.is_relative_to(crate) or shared)
            and sources[named].count(old) == 1):
        return named
    hits = [(path, text.count(old)) for path, text in sources.items()
            if path.is_relative_to(crate) and old in text]
    if len(hits) == 1 and hits[0][1] == 1:
        return hits[0][0]
    return None


def sync(copy: Path) -> None:
    copy.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["rsync", "-a", "--delete", "--exclude", "target", "--exclude", "node_modules",
         *[str(ROOT / name) for name in COPIED], f"{copy}/"],
        check=True,
    )
    vendor = copy / "vendor"
    if not vendor.exists():
        vendor.symlink_to(ROOT / "vendor")


def run(mutation: dict, path: Path, crate: Path, copies: queue.Queue,
        tests: list[str]) -> tuple[str, bool]:
    """Runs one mutation in a free copy; returns its report line and whether it counts as ok."""
    copy = copies.get()
    target = copy / path.relative_to(ROOT)
    original = target.read_text()
    try:
        target.write_text(original.replace(mutation["old"], mutation["new"]))
        child = subprocess.Popen(
            [*CAP, "cargo", "test", "--manifest-path", str(crate.relative_to(ROOT) / "Cargo.toml"),
             "--profile", "fast", "--no-fail-fast", *tests],
            cwd=copy, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            # Share the working tree's Showdown results (see oracle::run_batch_cached).
            env={**os.environ, "ORACLE_CACHE": str(ROOT / "target" / "oracle-cache")},
        )
        running.add(child)
        text, _ = child.communicate()
        running.discard(child)
    finally:
        target.write_text(original)
        copies.put(copy)
    name = mutation["name"] if crate.name == "engine" else f"{crate.name}:{mutation['name']}"
    # A syntax error has no code ("error: expected ..."), so look for cargo's summary too.
    if ("error[" in text or "could not compile" in text) and "test result" not in text:
        return f"{name}: does not compile", False
    failed = [line.split()[1] for line in text.splitlines()
              if line.startswith("test ") and line.endswith("FAILED")]
    counts = re.findall(r"(\d+ of \d+) (?:runs|battles) differ", text)
    # A test binary that crashes (a stack overflow, say) names no failing test.
    if not failed and child.returncode != 0:
        failed = [f"CRASHED (exit {child.returncode})"]
    if failed:
        return f"{name}: {failed} {counts}", True
    if "note" in mutation:
        return f"{name}: NOT CAUGHT (known: {mutation['note']})", True
    return f"{name}: NOT CAUGHT", False


def main() -> None:
    def stop(*_):
        for child in list(running):
            child.kill()
        sys.exit(1)

    signal.signal(signal.SIGTERM, stop)
    global CAP
    CAP = memory_cap()
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    jobs = 1
    for i, arg in enumerate(sys.argv):
        if arg == "--jobs":
            jobs = int(sys.argv[i + 1])
            args.remove(sys.argv[i + 1])
    specs = [a for a in args if a.endswith(".json")]
    wanted = {a for a in args if not a.endswith(".json")}
    if not specs:
        sys.exit(__doc__)
    tests = ["--test", "scenarios_vs_showdown"]
    if "--battles" in sys.argv:
        tests += ["--test", "battles_vs_showdown"]

    sources = {p: p.read_text() for p in (ROOT / "crates").rglob("*.rs") if "target" not in p.parts}
    work = []
    problems = 0
    for spec in specs:
        crate = spec_crate(spec)
        for mutation in json.loads(Path(spec).read_text()):
            if wanted and mutation["name"] not in wanted or "retired" in mutation:
                continue
            path = locate(mutation, crate, sources)
            if path is None:
                print(f"{mutation['name']}: 'old' not found exactly once, skipped", flush=True)
                problems += 1
            else:
                work.append((mutation, path, crate))

    copies: queue.Queue = queue.Queue()
    for n in range(min(jobs, len(work))):
        copy = MUTANTS / str(n)
        sync(copy)
        copies.put(copy)

    def report(item):
        line, ok = run(*item, copies, tests)
        with print_lock:
            print(line, flush=True)
        return ok

    try:
        with ThreadPoolExecutor(max_workers=max(1, copies.qsize())) as pool:
            results = list(pool.map(report, work))
    except KeyboardInterrupt:
        stop()
    problems += results.count(False)
    print(f"{len(work)} run, {results.count(True)} caught or known, {problems} to look at",
          flush=True)
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
