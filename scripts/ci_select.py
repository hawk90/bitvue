#!/usr/bin/env python3
"""Pick the CI jobs a change needs, from the files it touches (#727).

Reads `cargo metadata` and fuzz/Cargo.toml, so the dependency graph is never kept by hand.

Outputs (as `key=value` lines, appended to $GITHUB_OUTPUT when set):
  crates  JSON list for the rust-test matrix: every crate a changed crate is part of, through
          normal, build and dev dependencies (a test of crate X compiles X's dev-dependencies)
  vmaf    "true" when bitvue-metrics is in `crates` (rust-vmaf tests it with --features vmaf)
  decode  "true" when bitvue-decode is in `crates` (rust-vvdec / rust-ffmpeg)
  fuzz    "true" when fuzz/ or a crate the fuzz targets build changed
  app     "true" when a crate the sidecar binary builds changed (desktop E2E, Electron package)

The whole set runs when the event is not a pull request (a push to main keeps a full result for
every merged commit), or when a file every crate depends on changes (GLOBAL), or when a file
under crates/ belongs to no workspace member.

Usage:
  ci_select.py --event pull_request --files-json '["crates/bitvue-cli/src/main.rs"]'
  FILES='[...]' ci_select.py --event pull_request --files-env FILES
  ci_select.py --self-test
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Files that can change the result of any crate's tests.
GLOBAL = re.compile(
    r"^(Cargo\.toml|Cargo\.lock|rust-toolchain\.toml|\.cargo/|test_data/"
    r"|\.github/workflows/ci\.yml|\.github/actions/|scripts/ci_select\.py)"
)

# Workspace members without a rust-test job, with the reason.
NOT_TESTED = {
    "bitvue": "re-export facade, no tests",
    "bitvue-codecs": "re-export facade, no tests",
    "bitvue-benchmarks": "criterion benches only (compiled by rust-lint)",
    "bitvue-test-alloc": "test-only allocator, exercised by every other crate's tests",
    "abseil": "private fork, excluded everywhere (CLAUDE.md)",
}

APP_ROOT = "bitvue-sidecar"


def load_metadata() -> dict:
    out = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT, text=True
    )
    return json.loads(out)


class Graph:
    def __init__(self, meta: dict, fuzz_toml: dict):
        root = meta["workspace_root"].rstrip("/") + "/"
        self.members = {p["name"]: p for p in meta["packages"]}
        self.dirs = {
            n: str(Path(p["manifest_path"]).parent)[len(root):] for n, p in self.members.items()
        }
        self.all_deps = {
            n: {d["name"] for d in p["dependencies"] if d["name"] in self.members}
            for n, p in self.members.items()
        }
        self.build_deps = {
            n: {
                d["name"]
                for d in p["dependencies"]
                if d["name"] in self.members and d.get("kind") in (None, "build")
            }
            for n, p in self.members.items()
        }
        self.fuzz_roots = {
            name
            for name, spec in fuzz_toml.get("dependencies", {}).items()
            if isinstance(spec, dict) and "path" in spec and name in self.members
        }

    def tested(self) -> list[str]:
        return sorted(n for n in self.members if n not in NOT_TESTED)

    def dependents(self, crate: str) -> set[str]:
        """crate plus every member that depends on it, directly or not, by any dependency kind."""
        out, todo = {crate}, [crate]
        while todo:
            x = todo.pop()
            for n, deps in self.all_deps.items():
                if x in deps and n not in out:
                    out.add(n)
                    todo.append(n)
        return out

    def builds(self, roots: set[str]) -> set[str]:
        """roots plus everything they compile in a normal build (no dev-dependencies)."""
        out, todo = set(), list(roots)
        while todo:
            x = todo.pop()
            if x not in out:
                out.add(x)
                todo.extend(self.build_deps[x])
        return out

    def owner(self, path: str) -> str | None:
        best = None
        for n, d in self.dirs.items():
            if path.startswith(d + "/") and (best is None or len(d) > len(self.dirs[best])):
                best = n
        return best


def select(graph: Graph, event: str, files: list[str]) -> dict[str, str]:
    tested = graph.tested()
    full = event != "pull_request" or any(GLOBAL.match(f) for f in files)
    changed: set[str] = set()
    for f in files:
        if not f.startswith("crates/"):
            continue
        owner = graph.owner(f)
        if owner is None:
            full = True
        else:
            changed.add(owner)

    if full:
        crates = set(tested)
        changed = set(graph.members)
    else:
        crates = set()
        for c in changed:
            crates |= graph.dependents(c)
        crates &= set(tested)

    fuzz = any(f.startswith("fuzz/") for f in files) or bool(changed & graph.builds(graph.fuzz_roots))
    app = bool(changed & graph.builds({APP_ROOT}))
    return {
        "crates": json.dumps(sorted(crates)),
        "vmaf": str("bitvue-metrics" in crates).lower(),
        "decode": str("bitvue-decode" in crates).lower(),
        "fuzz": str(fuzz).lower(),
        "app": str(app).lower(),
    }


def emit(result: dict[str, str]) -> None:
    lines = [f"{k}={v}" for k, v in result.items()]
    print("\n".join(lines))
    gh_out = os.environ.get("GITHUB_OUTPUT")
    if gh_out:
        with open(gh_out, "a", encoding="utf-8") as fh:
            fh.write("\n".join(lines) + "\n")


# Every rust-test failure on a PR branch from 2026-10-31 to 2026-12-10 (replayed from the Actions
# history): the failing crate, the branch, and the files the branch changed against main, cut to
# one path per directory that matters (selection only looks at which crate owns a path). Each
# failing crate must still be selected; the cases with a GLOBAL file are also run without it, so
# they check the dependency graph and not only the full-set rule.
PAST_FAILURES = [
    ("bitvue-decode", "test/real-yuv-convert-tests", ["crates/bitvue-decode/tests/yuv_test.rs"]),
    ("bitvue-decode", "test/real-decoder-tests", ["crates/bitvue-decode/src/decoder.rs"]),
    ("bitvue-decode", "tmp/avx2-mutation", ["crates/bitvue-decode/src/strategy/avx2.rs"]),
    ("bitvue-sidecar", "refactor/ref-frame-bit-helper", ["crates/bitvue-av1-codec/src/symbol/inter.rs"]),
    ("bitvue-codecs-parser", "refactor/shared-neighbour-scan",
     ["crates/bitvue-av1-codec/src/tile/context/spatial_ref/mod.rs"]),
    ("bitvue-mcp", "fix/mcp-per-stream-file-360", ["crates/bitvue-mcp/src/tools.rs"]),
    ("bitvue-av1-codec", "feat/av1-frame-header-decoder-model",
     ["crates/bitvue-av1-codec/src/packet_headers.rs", "test_data/av1_aomenc_decoder_model.ivf"]),
    ("bitvue-sidecar", "fix/av1-delta-lf-591",
     ["crates/bitvue-av1-codec/src/tile/mod.rs", "crates/bitvue-sidecar/src/deblocking.rs",
      "frontend/services/bridge/frameAnalysis.ts", "test_data/av1_aomenc_delta_lf.ivf"]),
    ("bitvue-cli", "fix/av1-delta-lf-591",
     ["crates/bitvue-av1-codec/src/tile/mod.rs", "crates/bitvue-sidecar/src/deblocking.rs",
      "test_data/av1_aomenc_delta_lf.ivf"]),
    ("bitvue-decode", "fix/av1-delta-lf-591",
     ["crates/bitvue-av1-codec/src/tile/mod.rs", "crates/bitvue-sidecar/src/deblocking.rs",
      "test_data/av1_aomenc_delta_lf.ivf"]),
    ("bitvue-cli", "fix/ci-vvdec-cache-594", [".github/workflows/ci.yml"]),
    ("bitvue-decode", "fix/ci-vvdec-cache-594", [".github/workflows/ci.yml"]),
]


def self_test(graph: Graph) -> int:
    fails = 0

    def check(name: str, cond: bool, detail: str = "") -> None:
        nonlocal fails
        print(("ok   " if cond else "FAIL ") + name + ("" if cond else f": {detail}"))
        fails += 0 if cond else 1

    def sel(files: list[str], event: str = "pull_request") -> dict:
        r = select(graph, event, files)
        return {**r, "crates": set(json.loads(r["crates"]))}

    tested = set(graph.tested())
    check("19 tested crates (the matrix before #727)", len(tested) == 19, str(sorted(tested)))
    check("every member is tested or listed in NOT_TESTED", set(graph.members) == tested | set(NOT_TESTED))

    for crate, branch, files in PAST_FAILURES:
        r = sel(files)
        check(f"past failure {branch}: {crate} selected", crate in r["crates"], str(sorted(r["crates"])))
        local = [f for f in files if not GLOBAL.match(f)]
        if local != files and any(f.startswith("crates/") for f in local):
            r = sel(local)
            check(f"past failure {branch} without global files: {crate} selected", crate in r["crates"],
                  str(sorted(r["crates"])))

    r = sel(["crates/bitvue-cli/src/main.rs", "README.md"])
    check("leaf crate: only itself", r["crates"] == {"bitvue-cli"}, str(r["crates"]))
    check("leaf crate outside the app: no desktop/Electron, fuzz, vmaf, decode",
          (r["app"], r["fuzz"], r["vmaf"], r["decode"]) == ("false", "false", "false", "false"), str(r))

    r = sel(["crates/bitvue-engine/src/lib.rs"])
    check("engine: its dependents, app and fuzz", "bitvue-cli" in r["crates"] and r["app"] == "true"
          and r["fuzz"] == "true", str(r))

    r = sel(["crates/bitvue-hevc/src/lib.rs"])
    check("hevc: not in the sidecar build, so no desktop/Electron", r["app"] == "false", str(r))
    check("hevc: av1-codec tests use it as a dev-dependency", "bitvue-av1-codec" in r["crates"], str(r["crates"]))

    r = sel(["crates/bitvue-metrics/src/lib.rs"])
    check("metrics: vmaf job runs", r["vmaf"] == "true" and r["app"] == "true", str(r))

    for f in ["Cargo.lock", "test_data/x.ivf", ".github/actions/apt-sources/action.yml", "crates/README.md"]:
        r = sel([f])
        check(f"{f}: full set", r["crates"] == tested and r["fuzz"] == "true" and r["app"] == "true", str(r))

    r = sel(["crates/bitvue-cli/src/main.rs"], event="push")
    check("push to main: full set", r["crates"] == tested, str(r["crates"]))

    r = sel(["docs/USER_MANUAL.md", "frontend/src/App.tsx"])
    check("no crate change: empty matrix", r["crates"] == set() and r["app"] == "false", str(r))

    r = sel(["fuzz/fuzz_targets/obu_parser.rs"])
    check("fuzz/ only: fuzz job, no crate tests", r["fuzz"] == "true" and r["crates"] == set(), str(r))

    # build-electron-app.yml has a static `paths` list (a workflow-level filter cannot call this
    # script); it must name exactly the crates the sidecar builds.
    wf = (ROOT / ".github/workflows/build-electron-app.yml").read_text(encoding="utf-8")
    listed = set(re.findall(r"- 'crates/([^']+?)/\*\*'", wf))
    want = {graph.dirs[n].split("/", 1)[1] for n in graph.builds({APP_ROOT})}
    check("build-electron-app.yml paths list the sidecar's crates", listed == want,
          f"missing {sorted(want - listed)}, extra {sorted(listed - want)}")

    print("all passed" if fails == 0 else f"{fails} failed")
    return 1 if fails else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--event", default="pull_request")
    ap.add_argument("--files-json", help="JSON list of changed paths")
    ap.add_argument("--files-env", help="name of an environment variable holding that JSON list "
                    "(a long list can pass the per-argument length limit)")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()

    graph = Graph(load_metadata(), tomllib.loads((ROOT / "fuzz/Cargo.toml").read_text(encoding="utf-8")))
    if args.self_test:
        return self_test(graph)
    raw = os.environ[args.files_env] if args.files_env else args.files_json
    files = json.loads(raw or "[]")
    emit(select(graph, args.event, files))
    return 0


if __name__ == "__main__":
    sys.exit(main())
