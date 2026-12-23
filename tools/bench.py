#!/usr/bin/env python3
"""Compare two builds of PlumSpirit's benchmarks on this machine.

    cargo build --release -p plumspirit_engine --example edit_bench --example ladder
    python3 tools/bench.py OLD_TARGET NEW_TARGET [--notes 1000000,10000000] [--runs 3] [--cases a,b]
    python3 tools/bench.py NEW_TARGET                    one build only

OLD_TARGET and NEW_TARGET are Cargo target folders (they contain
release/examples). Runs alternate between the builds. The table shows the median
of each step and the peak memory; a case whose note fingerprints differ between
the builds is marked, because a faster wrong result is no result. Files,
playback and views: run `release/examples/ladder` directly.
"""
import argparse
import re
import statistics
import subprocess
import sys
from pathlib import Path

LINE = re.compile(r"^(\w+)\s+(\d+)\s+ms: (.*?)  undo (\d+) MB  peak (\d+) MB, then (\d+) MB  notes (\w+)(.*)$")
CASES = ["transpose", "stretch", "duplicate", "delete", "paste", "scan"]


def run(target, case, notes):
    exe = Path(target) / "release" / "examples" / "edit_bench"
    if not exe.exists():
        exe = exe.with_suffix(".exe")
    done = subprocess.run([exe, case, "--notes", str(notes)], capture_output=True, text=True)
    match = next(filter(None, map(LINE.match, done.stdout.splitlines())), None)
    if not match:
        reason = [l for l in (done.stderr + done.stdout).splitlines() if l.strip() and "RUST_BACKTRACE" not in l]
        return None, " / ".join(reason)[-160:]
    steps = {k: float(v) for k, v in (s.rsplit(" ", 1) for s in match[3].split(", "))}
    steps["peak MB"], steps["after MB"] = float(match[5]), float(match[6])
    return steps, match[7]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("targets", nargs="+")
    p.add_argument("--notes", default="1000000")
    p.add_argument("--runs", type=int, default=3)
    p.add_argument("--cases", default=",".join(CASES))
    a = p.parse_args()
    if len(a.targets) > 2:
        p.error("Give one or two target folders.")
    wrong = False
    print("| case | notes | step | " + " | ".join(["old", "new", "change"] if len(a.targets) == 2 else ["result"]) + " |")
    print("|---|---|---|" + "---|" * (3 if len(a.targets) == 2 else 1))
    for notes in map(int, a.notes.split(",")):
        for case in a.cases.split(","):
            seen = [[] for _ in a.targets]
            for _ in range(a.runs):
                for i, target in enumerate(a.targets):
                    seen[i].append(run(target, case, notes))
            failed = [next((r[1] for r in rows if r[0] is None), None) for rows in seen]
            prints = {r[1] for rows, bad in zip(seen, failed) if not bad for r in rows}
            if len(prints) > 1:
                wrong = True
                print(f"| {case} | {notes:,} | **notes differ: {sorted(prints)}** |")
            steps = next((rows[0][0] for rows, bad in zip(seen, failed) if not bad), {})
            for step in steps:
                cells = [
                    None if bad else statistics.median(r[0][step] for r in rows) for rows, bad in zip(seen, failed)
                ]
                shown = ["refused" if c is None else f"{c:,.0f}" for c in cells]
                if len(cells) == 2:
                    both = None not in cells and cells[0] > 0
                    shown.append(f"{(cells[1] / cells[0] - 1) * 100:+.0f} %" if both else "–")
                unit = "" if step.endswith("MB") else " ms"
                print(f"| {case} | {notes:,} | {step}{unit} | " + " | ".join(shown) + " |")
            for target, bad in zip(a.targets, failed):
                if bad:
                    print(f"\n{case}, {notes:,} notes, {target}: {bad}\n")
    sys.exit(wrong)


if __name__ == "__main__":
    main()
