#!/usr/bin/env python3
"""Per-crate production LINE coverage floors over the coverage job's reports (#580).

usage: check_coverage_floors.py <report dir> [--floors FILE] [--suggest]
  <report dir>  the `cargo llvm-cov --codecov` outputs, one <crate>.json per crate (CI: coverage/)
  --floors      floor file (default scripts/coverage_floors.json): {"<crate>": <min line %>, ...}
  --suggest     print floors from these reports (measured, rounded down, minus 0.5 %p) and exit

Counts only the crate's own crates/<crate>/src/ files, and in each file only the lines before the
first `#[cfg(test)]` (tests.rs / *_tests.rs / test_support.rs / src/**/tests/ skipped), as branch_coverage.py and
function_coverage.py do; the line numbers are read from this checkout, so run it on the commit the
reports came from. A codecov entry "hit/regions" counts as run when hit > 0.
Exit 1 when a crate with a floor has no report or measures below its floor.
"""
import glob, json, math, os, re, subprocess, sys

TEST_FILE = re.compile(r"(^|/)tests/|(^|/)(tests?|test_support)\.rs$|_tests?\.rs$")


def measure(report, crate, root):
    """(production lines, lines run) of crate in one codecov report."""
    with open(report) as fh:
        coverage = json.load(fh)["coverage"]
    marker = f"crates/{crate}/src/"
    total = run = 0
    for filename, lines in coverage.items():
        at = filename.find(marker)
        if at < 0:
            continue
        path = filename[at:]
        if TEST_FILE.search(path):
            continue
        try:
            text = open(os.path.join(root, path)).read().split("\n")
        except FileNotFoundError:
            continue  # a file this checkout no longer has
        cutoff = next((i + 1 for i, l in enumerate(text) if l.strip().startswith("#[cfg(test)]")),
                      len(text) + 1)
        for line, hits in lines.items():
            if int(line) >= cutoff:
                continue
            total += 1
            run += int(str(hits).split("/")[0]) > 0
    return total, run


def main():
    argv = sys.argv[1:]
    floors_path = None
    if "--floors" in argv:
        at = argv.index("--floors")
        floors_path = argv[at + 1] if at + 1 < len(argv) else None
        if floors_path is None:
            sys.exit(__doc__)
        del argv[at:at + 2]
    args = [a for a in argv if not a.startswith("--")]
    if len(args) != 1 or not os.path.isdir(args[0]):
        sys.exit(__doc__)
    reports = args[0]
    root = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
    floors_path = floors_path or os.path.join(root, "scripts/coverage_floors.json")

    measured = {}
    for report in sorted(glob.glob(os.path.join(reports, "*.json"))):
        crate = os.path.basename(report)[:-5]
        total, run = measure(report, crate, root)
        if total:
            measured[crate] = (total, run, 100 * run / total)

    if "--suggest" in sys.argv:
        print(json.dumps({c: round(math.floor(10 * pct) / 10 - 0.5, 1) for c, (_, _, pct) in measured.items()},
                         indent=2))
        return

    with open(floors_path) as fh:
        floors = {k: v for k, v in json.load(fh).items() if not k.startswith("_")}
    failed = []
    out = ["| crate | lines | run | line % | floor | |", "|---|--:|--:|--:|--:|---|"]
    for crate in sorted(set(floors) | set(measured)):
        floor = floors.get(crate)
        if crate not in measured:
            failed.append(crate)
            out.append(f"| {crate} | | | no report | {floor} | FAIL |")
            continue
        total, run, pct = measured[crate]
        verdict = "no floor" if floor is None else ("ok" if pct >= floor else "FAIL")
        if verdict == "FAIL":
            failed.append(crate)
        out.append(f"| {crate} | {total} | {run} | {pct:.1f} | {'' if floor is None else floor} | {verdict} |")
    print("\n".join(out))
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as fh:
            fh.write("## Production line coverage floors\n\n" + "\n".join(out) + "\n")
    if failed:
        sys.exit(f"\nbelow the floor or not measured: {', '.join(failed)} "
                 f"(raise coverage, or lower the floor in {os.path.relpath(floors_path, root)} with the reason)")
    print(f"\nall {len(floors)} floors met")


main()
